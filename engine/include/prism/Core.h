// Prism Engine — core types: ids, GUIDs, JSON alias, logging.
#pragma once

#include <algorithm>
#include <cassert>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <ctime>
#include <filesystem>
#include <format>
#include <functional>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include <nlohmann/json.hpp>

namespace prism {

namespace fs = std::filesystem;
using Json = nlohmann::ordered_json;
using ObjectId = uint32_t;
constexpr ObjectId kNullId = 0;

// 128-bit asset identifier, stored in <asset>.meta files as 32 hex digits.
struct Guid {
    uint64_t hi = 0, lo = 0;
    bool IsNull() const { return hi == 0 && lo == 0; }
    bool operator==(const Guid&) const = default;
    std::string ToString() const;
    static Guid Parse(std::string_view s);
    static Guid Generate();
};

struct GuidHash {
    size_t operator()(const Guid& g) const noexcept { return std::hash<uint64_t>()(g.hi * 1315423911u ^ g.lo); }
};

// ---------------------------------------------------------------------------
// Logging. Messages are kept in a ring buffer (shown in the editor Console)
// and mirrored to stdout / the debugger.
// ---------------------------------------------------------------------------
enum class LogLevel : int { Info = 0, Warning = 1, Error = 2, Exception = 3 };

struct LogEntry {
    LogLevel level;
    std::string message;
    double timestamp;
};

class Log {
public:
    static void Write(LogLevel level, std::string message);
    template <class... A> static void Info(std::format_string<A...> f, A&&... a) { Write(LogLevel::Info, std::format(f, std::forward<A>(a)...)); }
    template <class... A> static void Warn(std::format_string<A...> f, A&&... a) { Write(LogLevel::Warning, std::format(f, std::forward<A>(a)...)); }
    template <class... A> static void Error(std::format_string<A...> f, A&&... a) { Write(LogLevel::Error, std::format(f, std::forward<A>(a)...)); }

    // Snapshot access for UI. `version` increases on every change.
    static std::vector<LogEntry> Snapshot();
    static uint64_t Version();
    // Brings `mirror`, a copy of the log at `version` (~0: none yet), up to date and updates `version`: appends
    // what was written since and drops what fell off the front. Returns how many entries were dropped from the
    // front, or -1 when `mirror` was replaced as a whole (the log was cleared, or the copy was too old).
    static long long Sync(std::vector<LogEntry>& mirror, uint64_t& version);
    // Entries in the log now, by level (errors include exceptions).
    struct Counts { size_t info = 0, warnings = 0, errors = 0; };
    static Counts CountByLevel();
    // The newest entry; false when the log is empty.
    static bool Last(LogEntry& out);
    static void Clear();
    static void SetFile(const fs::path& path);   // empty: no log file
    // Waits until every message so far reached stdout and the log file (they are written on a background thread).
    static void Flush();
    // Number of errors and exceptions written since start (not reset by Clear); used for "Error Pause".
    static uint64_t ErrorCount();
};

// UTF helpers (UTF-8 <-> the platform's wide strings: UTF-16 on Windows, UTF-32 elsewhere).
std::wstring Widen(std::string_view utf8);
std::string Narrow(std::wstring_view wide);

// Case-insensitive ASCII comparison (_stricmp / strcasecmp).
int StrICmp(const char* a, const char* b);
// Broken-down local time (localtime_s / localtime_r).
std::tm LocalTime(std::time_t t);

// File helpers.
bool ReadTextFile(const fs::path& path, std::string& out);
bool WriteTextFile(const fs::path& path, std::string_view text);   // atomic: temp + rename
bool ReadBinaryFile(const fs::path& path, std::vector<uint8_t>& out);

// Standard base64 (RFC 4648) without line breaks.
std::string Base64Encode(const uint8_t* data, size_t size);
bool Base64Decode(std::string_view text, std::vector<uint8_t>& out);

}  // namespace prism
